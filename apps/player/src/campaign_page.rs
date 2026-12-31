//! The page of a season's campaign: 25 tracks in five columns of rising difficulty.

use gearbox_platform::{fs, thread};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Result;
use gearbox_gbx::map::MapHeader;
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::Texture;
use image::{RgbaImage, imageops};

use crate::controls::{Command, Device};
use crate::formatted;
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::maps::Entry;
use crate::race_hud::medals_earned;
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, Look, RED, Rounded, SKEW, WHITE, button, faded, leaning, menu_hints,
    race_time, window, world_map,
};
use crate::settings_page::tab_bar;
use crate::theme::{self, Art, Face, Medal, TileLine, TileShade};
use crate::world::{MedalTimes, medal_times};

const ROWS: usize = 5;
const COLUMNS: usize = 5;
const TRACKS: usize = ROWS * COLUMNS;
const SEASONS: [&str; 4] = ["Winter", "Spring", "Summer", "Fall"];
/// Where the packs keep the current campaign.
const CURRENT: &str = "Maps\\Campaigns\\CurrentQuarterly\\";
const MAP_FILE: &str = ".Map.Gbx";
/// How many tracks are read at the same time.
const READERS: usize = 4;

/// The colors of the difficulties, over the columns.
pub const DIFFICULTIES: [Color; COLUMNS] =
    [WHITE, [110, 250, 160, 255], [0, 51, 255, 255], [255, 0, 0, 255], [0, 0, 0, 255]];
const CELL: [f32; 2] = [35.5, 9.5];
/// From a cell to the next one.
const PITCH: [f32; 2] = [36.0, 11.5];
/// The height of the colored bars, from which the grid leans.
const BARS: f32 = 5.0;
/// The top left corner of the grid.
const GRID: [f32; 2] = [-125.37, 0.25];
const SELECTED: Color = [0, 50, 40, 255];
const NUMBER: Color = [0, 95, 70, 255];
const NUMBER_NOT_DRIVEN: Color = [0, 155, 95, 153];
/// The picture of the selected track.
const CARD: [f32; 4] = [105.0 - 45.55, -25.0, 91.1, 69.0];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    /// Inside the game's packs.
    Packed(String),
}

impl Source {
    /// A file with the track, unpacked first if need be.
    pub fn file(&self, packs: Option<&PackSet>) -> Result<PathBuf> {
        let (path, packs) = match (self, packs) {
            (Self::File(path), _) => return Ok(path.clone()),
            (Self::Packed(path), Some(packs)) => (path, packs),
            (Self::Packed(_), None) => anyhow::bail!("the packs of the game cannot be read"),
        };
        let folder = gearbox_platform::dirs::temp_dir().join("gearbox-campaign");
        fs::create_dir_all(&folder)?;
        let file = folder.join(path.rsplit('\\').next().unwrap_or(path));
        fs::write(&file, packs.read_path(path)?)?;
        Ok(file)
    }

    pub fn read(&self, packs: Option<&PackSet>) -> Result<Vec<u8>> {
        match self {
            Self::File(path) => Ok(fs::read(path)?),
            Self::Packed(path) => match packs {
                Some(packs) => packs.read_path(path),
                None => anyhow::bail!("the packs of the game cannot be read"),
            },
        }
    }
}

/// The current campaign, with the tracks of each difficulty.
pub struct Season {
    pub name: String,
    pub tracks: [Vec<Source>; COLUMNS],
}

/// What a track's file says about it.
struct Details {
    name: Option<String>,
    uid: Option<String>,
    medals: MedalTimes,
    picture: Option<RgbaImage>,
}

struct Track {
    source: Source,
    details: Option<Details>,
}

/// The years and seasons of the campaigns in their order, with the places in the grid.
type Campaigns = BTreeMap<(u32, usize), Vec<Option<Track>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    Play(Source),
    /// Prepare a match on this track.
    WithFriends(Source),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Cell(usize),
    Previous,
    Next,
    WithFriends,
    Close,
    Tab(usize),
}

impl Focus {
    const OTHERS: [Self; 7] = [
        Self::Previous,
        Self::Next,
        Self::WithFriends,
        Self::Close,
        Self::Tab(0),
        Self::Tab(1),
        Self::Tab(2),
    ];

    /// The number the mouse finds it by.
    fn number(self) -> usize {
        match self {
            Self::Cell(cell) => cell,
            other => {
                TRACKS + Self::OTHERS.iter().position(|&focus| focus == other).unwrap_or(Self::OTHERS.len())
            }
        }
    }

    fn from_number(number: usize) -> Option<Self> {
        match number.checked_sub(TRACKS) {
            None => Some(Self::Cell(number)),
            Some(other) => Self::OTHERS.get(other).copied(),
        }
    }
}

pub struct CampaignPage {
    campaigns: Campaigns,
    open: (u32, usize),
    focus: Focus,
    /// The track whose picture the card shows, for the pictures share a place.
    shown: Option<((u32, usize), usize)>,
    times: HashMap<String, u32>,
    mask: Arc<RgbaImage>,
    packs: Option<PathBuf>,
    /// The season whose picture the header shows.
    header: Option<usize>,
    /// How many tracks are still being read.
    awaited: usize,
    found: Receiver<((u32, usize), usize, Option<Details>)>,
    sender: Sender<((u32, usize), usize, Option<Details>)>,
}

impl CampaignPage {
    /// Find the campaign in the packs and those among the player's tracks.
    pub fn new(packs: Option<&PackSet>, folder: &Path, entries: &[Entry]) -> Self {
        let mut campaigns = Campaigns::new();
        for entry in entries {
            let Some((season, number)) = numbered(&entry.name) else { continue };
            let tracks = campaigns.entry(season).or_insert_with(empty);
            let track = Track { source: Source::File(entry.path.clone()), details: None };
            tracks[number - 1].get_or_insert(track);
        }
        let packed = packs.map(|packs| packs.paths().collect()).unwrap_or_default();
        let ids = entries.iter().filter_map(|entry| match without_id(&entry.name) {
            (name, Some(id)) if numbered(name).is_none() => Some((name, id)),
            _ => None,
        });
        let packed = current(packed, &ids.collect());
        if let Some((season, _)) = packed.first().and_then(|path| numbered(map_name(path))) {
            let track = |path| Some(Track { source: Source::Packed(path), details: None });
            let mut tracks: Vec<_> = packed.into_iter().take(TRACKS).map(track).collect();
            tracks.resize_with(TRACKS, || None);
            campaigns.insert(season, tracks);
        }
        let open = campaigns.keys().next_back().copied().unwrap_or_default();
        let mask = packs.and_then(|packs| theme::track_mask(packs, 1).ok());
        let (sender, found) = channel();
        Self {
            campaigns,
            open,
            focus: Focus::Cell(0),
            shown: None,
            times: HashMap::new(),
            mask: Arc::new(mask.unwrap_or_else(|| RgbaImage::from_pixel(544, 412, image::Rgba([255; 4])))),
            packs: packs.map(|_| folder.to_path_buf()),
            header: None,
            awaited: 0,
            found,
            sender,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.campaigns.is_empty()
    }

    pub fn current_season(&self) -> Option<Season> {
        let (&(year, season), tracks) = self.campaigns.last_key_value()?;
        let of_difficulty = |color: usize| {
            let tracks = tracks.iter().skip(color * ROWS).take(ROWS).flatten();
            tracks.map(|track| track.source.clone()).collect()
        };
        let name = format!("{} {year}", SEASONS[season]);
        Some(Season { name, tracks: std::array::from_fn(of_difficulty) })
    }

    /// Whether tracks still come in.
    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        self.awaited > 0
    }

    /// Select the track after this one, if the campaign has it.
    pub fn next_track(&mut self) -> Option<Source> {
        let (cell, source) =
            (self.selected() + 1..TRACKS).find_map(|cell| Some((cell, self.track(cell)?.source.clone())))?;
        self.focus = Focus::Cell(cell);
        Some(source)
    }

    pub fn has_next_track(&self) -> bool {
        (self.selected() + 1..TRACKS).any(|cell| self.track(cell).is_some())
    }

    /// Show the page with the best times so far.
    pub fn enter(&mut self, times: HashMap<String, u32>) {
        self.times = times;
        self.read();
    }

    fn turn_to(&mut self, season: Option<(u32, usize)>) {
        let Some(season) = season else { return };
        (self.open, self.focus) = (season, Focus::Cell(0));
        self.focus = Focus::Cell(self.tracks().iter().position(Option::is_some).unwrap_or(0));
        self.read();
    }

    fn previous(&self) -> Option<(u32, usize)> {
        self.campaigns.range(..self.open).next_back().map(|(&season, _)| season)
    }

    fn next(&self) -> Option<(u32, usize)> {
        self.campaigns.range(self.open..).nth(1).map(|(&season, _)| season)
    }

    fn tracks(&self) -> &[Option<Track>] {
        self.campaigns.get(&self.open).map_or(&[], Vec::as_slice)
    }

    fn track(&self, cell: usize) -> Option<&Track> {
        self.tracks().get(cell)?.as_ref()
    }

    /// The track on the card, which stays when a button is selected.
    fn selected(&self) -> usize {
        match (self.focus, self.shown) {
            (Focus::Cell(cell), _) => cell,
            (_, Some((season, cell))) if season == self.open => cell,
            _ => 0,
        }
    }

    /// Read the open campaign's tracks in the background, unless that happened before.
    fn read(&mut self) {
        if self.awaited > 0 {
            return;
        }
        let missing: Vec<(usize, Source)> = self
            .tracks()
            .iter()
            .enumerate()
            .filter_map(|(cell, track)| Some((cell, track.as_ref()?)))
            .filter(|(_, track)| track.details.is_none())
            .map(|(cell, track)| (cell, track.source.clone()))
            .collect();
        self.awaited = missing.len();
        for reader in 0..READERS.min(missing.len()) {
            let work: Vec<_> = missing.iter().skip(reader).step_by(READERS).cloned().collect();
            let (season, sender, mask) = (self.open, self.sender.clone(), self.mask.clone());
            let folder = self.packs.clone();
            thread::spawn(move || {
                let packs = folder.and_then(|folder| PackSet::open(&folder).ok());
                for (cell, source) in work {
                    let file = source.read(packs.as_ref());
                    let details =
                        file.inspect_err(|error| gearbox_platform::log!("campaign: {error:#}")).ok();
                    let details = details.map(|file| details_of(&file, &mask));
                    if sender.send((season, cell, details)).is_err() {
                        return;
                    }
                }
            });
        }
    }

    /// Take what was read, and show the selected track's picture and the season's header.
    pub fn follow(&mut self, hud: &mut Hud, packs: Option<&PackSet>) {
        for (season, cell, details) in self.found.try_iter() {
            self.awaited -= 1;
            let track = self.campaigns.get_mut(&season).and_then(|tracks| tracks[cell].as_mut());
            if let Some(track) = track {
                track.details = details;
            }
            if self.shown == Some((season, cell)) {
                self.shown = None;
            }
        }
        if self.awaited == 0 && self.tracks().iter().flatten().all(|track| track.details.is_none()) {
            // Another season was still being read when this one opened.
            self.read();
        }
        let (cell, season) = (self.selected(), self.open.1);
        if self.shown != Some((self.open, cell)) {
            let picture = self.track(cell).and_then(|track| track.details.as_ref()?.picture.clone());
            hud.add_image(Art::CampaignTrack, picture.unwrap_or_else(|| RgbaImage::new(1, 1)));
            self.shown = Some((self.open, cell));
        }
        if self.header != Some(season)
            && let Some(packs) = packs
        {
            self.header = Some(season);
            if let Err(error) = theme::show_campaign_header(hud, packs, SEASONS[season]) {
                gearbox_platform::log!("campaign: {error:#}");
            }
        }
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        match (self.focus, command) {
            (_, Command::Back) => return Outcome::Leave,
            (_, Command::Select) => return self.press(),
            (Focus::Cell(cell), Command::Left) if cell >= ROWS => self.focus = Focus::Cell(cell - ROWS),
            (Focus::Cell(cell), Command::Right) if cell + ROWS < TRACKS => {
                self.focus = Focus::Cell(cell + ROWS);
            }
            (Focus::Cell(cell), Command::Up) if cell % ROWS > 0 => self.focus = Focus::Cell(cell - 1),
            (Focus::Cell(cell), Command::Down) if cell % ROWS < ROWS - 1 => {
                self.focus = Focus::Cell(cell + 1);
            }
            (Focus::Cell(_), Command::Down) => self.focus = self.footer(0, 1),
            (Focus::Cell(_), _) => {}
            (_, Command::Up) => self.focus = Focus::Cell(self.selected()),
            (Focus::Previous, Command::Right) => self.focus = self.footer(1, 1),
            (Focus::Next, Command::Right) => self.focus = Focus::WithFriends,
            (Focus::WithFriends, Command::Left) => self.focus = self.footer(1, -1),
            (Focus::Next, Command::Left) => self.focus = self.footer(0, 1),
            _ => {}
        }
        Outcome::Stay
    }

    /// The first button at the bottom that is there, from a place on in a direction.
    fn footer(&self, from: isize, by: isize) -> Focus {
        let buttons = [
            (Focus::Previous, self.previous().is_some()),
            (Focus::Next, self.next().is_some()),
            (Focus::WithFriends, true),
        ];
        let mut place = from;
        while let Ok(index) = usize::try_from(place)
            && let Some(&(button, is_there)) = buttons.get(index)
        {
            if is_there {
                return button;
            }
            place += by;
        }
        Focus::WithFriends
    }

    pub fn point(&mut self, number: usize) {
        if let Some(focus) = Focus::from_number(number) {
            self.focus = focus;
        }
    }

    fn press(&mut self) -> Outcome {
        let track = self.track(self.selected()).map(|track| track.source.clone());
        match self.focus {
            Focus::Cell(_) => return track.map_or(Outcome::Stay, Outcome::Play),
            Focus::WithFriends => return track.map_or(Outcome::Stay, Outcome::WithFriends),
            Focus::Previous => self.turn_to(self.previous()),
            Focus::Next => self.turn_to(self.next()),
            Focus::Close => return Outcome::Leave,
            Focus::Tab(_) => {}
        }
        Outcome::Stay
    }

    /// The best time on a track and how many medals it earned.
    fn result(&self, track: &Track) -> (Option<u32>, usize) {
        let Some(details) = &track.details else { return (None, 0) };
        let time = details.uid.as_ref().and_then(|uid| self.times.get(uid)).copied();
        (time, medals_earned(time, details.medals))
    }
}

fn empty() -> Vec<Option<Track>> {
    (0..TRACKS).map(|_| None).collect()
}

fn season_name((year, season): (u32, usize)) -> String {
    format!("{} {year}", SEASONS[season])
}

/// A track's name without its id on Trackmania Exchange, which its files from there end with.
fn without_id(name: &str) -> (&str, Option<u32>) {
    let id = |text: &str| text.strip_prefix('(')?.strip_suffix(')')?.parse().ok();
    let parts = name.rsplit_once('_').and_then(|(name, text)| Some((name, id(text)?)));
    parts.map_or((name, None), |(name, id)| (name, Some(id)))
}

/// The season and the number in the name of a campaign's track, like "Fall 2026 - 07".
fn numbered(name: &str) -> Option<((u32, usize), usize)> {
    let (name, _) = without_id(name);
    let (campaign, number) = name.split_once(" - ")?;
    let (season, year) = campaign.split_once(' ')?;
    let season = SEASONS.iter().position(|&known| known == season)?;
    let is_number = |text: &str, digits| text.len() == digits && text.bytes().all(|b| b.is_ascii_digit());
    let known = is_number(year, 4) && is_number(number, 2);
    let number = number.parse().ok().filter(|number| known && (1..=TRACKS).contains(number))?;
    Some(((year.parse().ok()?, season), number))
}

fn map_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path).trim_end_matches(MAP_FILE)
}

/// The packed tracks of the current campaign, the numbered ones first. The names of the others don't
/// tell their order, but the ids of the player's copies from Trackmania Exchange do.
fn current(paths: Vec<String>, ids: &HashMap<&str, u32>) -> Vec<String> {
    let mut tracks: Vec<String> =
        paths.into_iter().filter(|path| path.starts_with(CURRENT) && path.ends_with(MAP_FILE)).collect();
    tracks.sort_by_cached_key(|path| {
        let name = map_name(path);
        let id = ids.get(name).copied().unwrap_or(u32::MAX);
        (numbered(name).is_none(), id, path.clone())
    });
    tracks.dedup();
    tracks
}

fn details_of(file: &[u8], mask: &RgbaImage) -> Details {
    let mut header = MapHeader::read(file).unwrap_or_default();
    let picture =
        header.thumbnail.take().and_then(|file| Texture::decode("thumbnail", file).ok()?.rgba8().ok());
    // Tracks keep their pictures upside down.
    let picture = picture.map(|picture| theme::cut(&imageops::flip_vertical(&picture), mask));
    let name = header.name.as_deref().map(formatted::plain);
    Details { name, medals: medal_times(&header), uid: header.uid, picture }
}

/// The area of a cell, like [`Hud::rect`]'s.
fn cell_area(cell: usize) -> [f32; 4] {
    let (column, row) = ((cell / ROWS) as f32, (cell % ROWS) as f32);
    let top = GRID[1] - row * PITCH[1];
    let left = GRID[0] + column * PITCH[0] + (top - BARS) * SKEW;
    [left, top - CELL[1] / 2.0, CELL[0], CELL[1]]
}

pub fn draw(hud: &mut Hud, page: &CampaignPage, error: Option<&str>, device: Device) {
    world_map(hud);
    let is_closing = page.focus == Focus::Close;
    window(hud, Art::CampaignHeader, true, is_closing, Focus::Close.number());
    let title = Style::new(Face::Title, 13.0, WHITE).italic();
    hud.text_within(&season_name(page.open).to_uppercase(), leaning([-126.5, 61.5]), 150.0, title);
    let tabs = ["MEDALS", "WORLD", "CLUBS"];
    tab_bar(hud, leaning([-125.5, 34.5]), &tabs, 0, device, |tab| Focus::Tab(tab).number());

    for (column, color) in DIFFICULTIES.into_iter().enumerate() {
        const BAR: [f32; 2] = [34.08, 2.13];
        let left = GRID[0] + column as f32 * PITCH[0] + 1.5;
        let look = Look { fill: color, line: None, rounded: Rounded::No };
        button(hud, [left, BARS, BAR[0], BAR[1]], &look);
    }
    for cell in 0..TRACKS {
        draw_cell(hud, page, cell);
    }
    draw_card(hud, page);
    draw_footer(hud, page);
    if let Some(error) = error {
        let red = Style::new(Face::Label, 3.0, RED).italic();
        hud.text_within(error, leaning([-125.0, 19.0]), 250.0, red);
    }
    menu_hints(hud, device);
}

fn draw_cell(hud: &mut Hud, page: &CampaignPage, cell: usize) {
    /// The right end of the medals, from the left end of the cell.
    const MEDALS: f32 = 34.1;
    const MEDAL: f32 = 9.1;
    const MEDAL_STEP: f32 = 2.08;
    let area = cell_area(cell);
    let [left, y, ..] = area;
    let focus = Focus::Cell(cell);
    let share = hud.fade(("campaign", cell), page.focus == focus, BUTTON_FADE_SECONDS);
    let (time, medals) = page.track(cell).map_or((None, 0), |track| page.result(track));
    let (opacity, number) = if time.is_some() { (0.9, NUMBER) } else { (0.6, NUMBER_NOT_DRIVEN) };
    let rounded = match cell {
        0 => Rounded::Start,
        _ if cell == TRACKS - 1 => Rounded::End,
        _ => Rounded::No,
    };
    let look = Look { fill: mix(faded(WHITE, opacity), SELECTED, share), line: None, rounded };
    button(hud, area, &look);
    let style = Style::new(Face::Title, 6.5, mix(number, WHITE, share)).italic();
    hud.text(&format!("{:02}", cell + 1), [left + 3.7, y], style);
    // From the worst to the best, which lies on top.
    for (place, medal) in Medal::ALL.into_iter().rev().take(medals).enumerate() {
        let right = left + MEDALS - (medals - 1 - place) as f32 * MEDAL_STEP;
        hud.picture(Art::Medal(medal), [right - MEDAL, y + 0.8, MEDAL, MEDAL], WHITE);
    }
    if page.track(cell).is_some() {
        hud.hot(area, focus.number());
    }
}

/// The selected track's picture, name and best time, and the next medal to earn.
fn draw_card(hud: &mut Hud, page: &CampaignPage) {
    let [left, y, width, height] = CARD;
    let middle = left + width / 2.0;
    let at = |[across, up]: [f32; 2]| [middle + across + up * SKEW, y + up];
    let cell = page.selected();
    let track = page.track(cell);
    let details = track.and_then(|track| track.details.as_ref());
    let (time, medals) = track.map_or((None, 0), |track| page.result(track));
    hud.picture(Art::CampaignTrack, CARD, WHITE);
    let shade = if time.is_some() || details.is_none() { TileShade::TrackFull } else { TileShade::TrackTop };
    hud.picture(Art::TileShade(shade), CARD, faded(DARK, 0.6));
    hud.picture(Art::TileLine(TileLine::Track), CARD, WHITE);
    let name = details.and_then(|details| details.name.clone());
    let name = name.unwrap_or_else(|| format!("{} - {:02}", season_name(page.open), cell + 1));
    let title = Style::new(Face::Title, 5.0, WHITE).italic();
    hud.text_within(&name.to_uppercase(), at([-width * 0.38, height * 0.39]), width * 0.75, title);
    let Some(time) = time else { return };
    let label = Style::new(Face::Label, 6.0, WHITE).italic();
    hud.text(&race_time(time), at([0.0, 0.0]), label.align(Align::Center));

    let Some(next) = Medal::ALL.into_iter().rev().nth(medals).filter(|&medal| medal != Medal::Author) else {
        return;
    };
    let limit = Medal::ALL.iter().position(|&medal| medal == next);
    let Some(limit) = limit.and_then(|place| details?.medals[place]) else { return };
    let footer_width = width - height * SKEW + 1.0;
    let footer = [footer_width, footer_width * 96.0 / 956.0];
    let up = (footer[1] - height) / 2.0 + 0.4;
    let place = at([-footer[0] / 2.0, up]);
    hud.picture(Art::TrackFooter, [place[0], place[1], footer[0], footer[1]], WHITE);
    let label = Style { size: 4.0, ..label };
    hud.text("NEXT MEDAL", at([5.0 - footer[0] / 2.0, up + 7.2]), label);
    hud.text(&race_time(limit), at([14.0 - footer[0] / 2.0, up]), Style { color: DARK, ..label });
    let [x, medal_y] = at([5.5 - footer[0] / 2.0, up + 1.0]);
    hud.picture(Art::Medal(next), [x, medal_y, footer[1], footer[1]], WHITE);
}

/// The other campaigns, and the match on the selected track.
fn draw_footer(hud: &mut Hud, page: &CampaignPage) {
    const Y: f32 = -71.5;
    const ICON: f32 = 7.0;
    const RIGHT: f32 = 42.65;
    const FRIENDS: [f32; 4] = [65.8, Y, 59.6, 7.0];
    for (focus, season, art) in
        [(Focus::Previous, page.previous(), Art::ArrowLeft), (Focus::Next, page.next(), Art::ArrowRight)]
    {
        let Some(season) = season else { continue };
        let share = hud.fade(("campaigns", focus.number()), page.focus == focus, BUTTON_FADE_SECONDS);
        let style = Style::new(Face::Title, 5.0, faded(WHITE, 0.6 + 0.4 * share)).italic();
        let name = season_name(season).to_uppercase();
        let width = hud.width(&name, style) + ICON + 1.5;
        let left = if focus == Focus::Previous { -139.0 } else { RIGHT - width };
        let (icon, text) =
            if focus == Focus::Previous { (left, left + ICON + 1.0) } else { (RIGHT - ICON, left) };
        hud.picture(art, [icon, Y, ICON, ICON], style.color);
        hud.text(&name, [text, Y], style);
        hud.hot([left, Y, width, 9.0], focus.number());
    }
    let focus = Focus::WithFriends;
    let share = hud.fade(("campaigns", focus.number()), page.focus == focus, BUTTON_FADE_SECONDS);
    let green = Style::new(Face::Label, 1.0, GREEN).italic().align(Align::Center);
    hud.text("UP TO 8 PLAYERS WITH ONLY 1 CONTROLLER", leaning([108.0, -66.0]), green);
    let look = Look {
        fill: mix(faded(WHITE, 0.9), SELECTED, share),
        line: (share > 0.0).then(|| faded(WHITE, share)),
        rounded: Rounded::Both,
    };
    button(hud, FRIENDS, &look);
    let color = mix(NUMBER, WHITE, share);
    let style = Style::new(Face::Title, 2.5, color).italic();
    hud.text("PLAY WITH FRIENDS", [FRIENDS[0] + 5.3, Y], style);
    hud.picture(Art::HotSeat, [FRIENDS[0] + 49.8, Y, 5.0, 5.0], color);
    hud.hot(FRIENDS, focus.number());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(names: &[&str]) -> CampaignPage {
        let entries: Vec<Entry> = names.iter().map(|name| Entry::named(name)).collect();
        CampaignPage::new(None, Path::new(""), &entries)
    }

    #[test]
    fn only_a_campaigns_own_tracks_have_a_number() {
        assert_eq!(numbered("Fall 2026 - 07"), Some(((2026, 3), 7)));
        assert_eq!(numbered("Winter 2025 - 25_(361913)"), Some(((2025, 0), 25)));
        for other in
            ["Summer 2025 - 23 (Wet Icy Wood)", "Fall 2026 - 26", "Fall 2026 - 00", "Egypt 2026", "Fall - 01"]
        {
            assert_eq!(numbered(other), None, "{other}");
        }
    }

    #[test]
    fn packed_tracks_without_a_number_come_last() {
        let paths = ["Czech Republic 2026", "Egypt 2026", "Fall 2026 - 02", "Fall 2026 - 01"];
        let paths = paths.iter().map(|name| format!("{CURRENT}{name}{MAP_FILE}")).collect();
        let ids = [without_id("Czech Republic 2026_(361937)"), without_id("Egypt 2026_(361935)")];
        let tracks = current(paths, &ids.map(|(name, id)| (name, id.unwrap())).into());
        assert_eq!(
            tracks.iter().map(|path| map_name(path)).collect::<Vec<_>>(),
            ["Fall 2026 - 01", "Fall 2026 - 02", "Egypt 2026", "Czech Republic 2026"]
        );
    }

    #[test]
    fn the_selection_moves_by_columns_and_reaches_the_other_campaigns() {
        let mut page = page(&["Summer 2026 - 03", "Fall 2026 - 01", "Fall 2026 - 06"]);
        assert_eq!(page.open, (2026, 3));
        page.command(Command::Right);
        assert_eq!(page.focus, Focus::Cell(5));
        assert_eq!(page.command(Command::Select), Outcome::Play(Source::File("Fall 2026 - 06".into())));
        for _ in 0..5 {
            page.command(Command::Down);
        }
        assert_eq!(page.focus, Focus::Previous);
        page.command(Command::Right);
        assert_eq!(page.focus, Focus::WithFriends);
        page.command(Command::Left);
        assert_eq!(page.focus, Focus::Previous);
        page.command(Command::Select);
        assert_eq!((page.open, page.focus), ((2026, 2), Focus::Cell(2)));
        // An empty place has nothing to play.
        page.command(Command::Up);
        assert_eq!(page.command(Command::Select), Outcome::Stay);
        assert_eq!(Focus::from_number(Focus::Tab(1).number()), Some(Focus::Tab(1)));
        assert_eq!(page.command(Command::Back), Outcome::Leave);
    }
}
