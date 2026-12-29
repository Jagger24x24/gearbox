//! The page to play on this network: the servers that were found, an address to type, and a server of
//! one's own.

use std::path::Path;

use winit::keyboard::KeyCode;

use crate::controls::{Command, Device};
use crate::hud::{Align, Hud, Style, mix};
use crate::icons::hints;
use crate::online::{Found, Guests, Search};
use crate::play_page::{BACK, TABS, back_press, page_back_button};
use crate::question;
use crate::save_window::{BUTTON, BUTTON_SELECTED};
use crate::screens::{BUTTON_FADE_SECONDS, GREEN, RED, WHITE, faded, world_map};
use crate::settings_page::tab_bar;
use crate::theme::Face;

const LEFT: f32 = -122.0;
const WIDTH: f32 = 244.0;
const FIRST_ROW: f32 = 36.0;
const ROW: f32 = 10.0;
/// More don't fit above the button that leads back.
const MOST_SERVERS: usize = 6;
const LONGEST_ADDRESS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Host(Guests),
    Address,
    Search,
    Server(usize),
    Back,
}

impl Row {
    /// The rows above the servers.
    const FIRST: [Self; 4] =
        [Self::Host(Guests::Gearbox), Self::Host(Guests::Trackmania), Self::Address, Self::Search];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Choose a track to play with others.
    Host(Guests),
    Join(String),
}

#[derive(Default)]
pub struct NetworkPage {
    search: Option<Search>,
    found: Vec<Found>,
    address: String,
    selected: usize,
    /// What the player waits for.
    pub waiting: Option<&'static str>,
    pub error: Option<String>,
}

impl NetworkPage {
    /// Look for servers again.
    pub fn open(&mut self, packs: &Path) {
        self.waiting = None;
        self.search = Some(Search::start(packs));
    }

    /// Take in what the search found.
    pub fn follow(&mut self) {
        let Some(found) = self.search.as_ref().and_then(Search::take) else { return };
        self.search = None;
        match found {
            Ok(found) => self.found = found.into_iter().take(MOST_SERVERS).collect(),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        self.selected = self.selected.min(self.last());
    }

    fn last(&self) -> usize {
        Row::FIRST.len() + self.found.len()
    }

    fn row(&self) -> Row {
        match self.selected {
            row if row == self.last() => Row::Back,
            row => Row::FIRST.get(row).copied().unwrap_or(Row::Server(row.saturating_sub(Row::FIRST.len()))),
        }
    }

    /// Write a key into the address, and return whether it did.
    pub fn catch_key(&mut self, key: KeyCode, text: &str) -> bool {
        if self.row() != Row::Address || self.waiting.is_some() {
            return false;
        }
        if key == KeyCode::Backspace {
            self.address.pop();
            return true;
        }
        let fits = |letter: &char| letter.is_ascii_alphanumeric() || ".:-".contains(*letter);
        let letters: String = text.chars().filter(fits).collect();
        let room = LONGEST_ADDRESS - self.address.len();
        self.address.extend(letters.chars().take(room));
        !letters.is_empty()
    }

    pub fn command(&mut self, command: Command, packs: &Path) -> Outcome {
        if self.waiting.is_some() && command != Command::Back {
            return Outcome::Stay;
        }
        match command {
            Command::Up => self.selected = self.selected.checked_sub(1).unwrap_or(self.last()),
            Command::Down => self.selected = (self.selected + 1) % (self.last() + 1),
            Command::Back => return Outcome::Leave,
            Command::Select => return self.press(packs),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn point(&mut self, entry: usize) {
        if entry <= self.last() {
            self.selected = entry;
        }
    }

    fn press(&mut self, packs: &Path) -> Outcome {
        self.error = None;
        match self.row() {
            Row::Host(guests) => return Outcome::Host(guests),
            Row::Search => self.open(packs),
            Row::Address if self.address.is_empty() => {
                self.error = Some("Type the address of a server first.".into());
            }
            Row::Address => return Outcome::Join(self.address.clone()),
            Row::Server(server) => return Outcome::Join(self.found[server].address.clone()),
            Row::Back => return Outcome::Leave,
        }
        Outcome::Stay
    }
}

pub fn draw(hud: &mut Hud, page: &NetworkPage, device: Device) {
    world_map(hud);
    tab_bar(hud, TABS, &["LOCAL NETWORK"], 0, device, |_| question::NOTHING);
    let cursor = if page.row() == Row::Address && hud.time() % 1.0 < 0.5 { "|" } else { "" };
    let address = format!("{}{cursor}", page.address);
    let search = if page.search.is_some() { "SEARCHING ..." } else { "SEARCH AGAIN" };
    let own = [
        ("PLAY A TRACK WITH OTHERS", "Gearbox players can join you".to_string()),
        ("... AND WITH TRACKMANIA", "Trackmania players can join you too".to_string()),
        ("JOIN AN ADDRESS", if address.is_empty() { "For example 192.168.1.20".into() } else { address }),
        (search, String::new()),
    ];
    for (row, (title, detail)) in own.iter().enumerate() {
        draw_row(hud, page, row, title, detail);
    }
    for (place, server) in page.found.iter().enumerate() {
        let players = server.players.map(|players| match players {
            1 => "1 player".to_string(),
            players => format!("{players} players"),
        });
        let track = server.track.as_deref().map(crate::formatted::plain);
        let details: Vec<_> = track.into_iter().chain(players).chain([server.address.clone()]).collect();
        let name = crate::formatted::plain(&server.name);
        draw_row(hud, page, Row::FIRST.len() + place, &name.to_uppercase(), &details.join("   "));
    }
    let style = Style::new(Face::Regular, 4.0, WHITE).align(Align::Center);
    let below = [0.0, BACK[1] + 12.0];
    if let Some(error) = &page.error {
        hud.text_in_lines(error, below, 220.0, Style { color: RED, ..style });
    } else if let Some(waiting) = page.waiting {
        hud.text(waiting, below, style);
    } else if page.search.is_none() && page.found.is_empty() {
        hud.text("No servers were found.", below, Style { color: faded(WHITE, 0.6), ..style });
    }
    page_back_button(hud, page.row() == Row::Back, page.last());
    back_press(hud, BACK, device);
    let [select, back] = [Command::Select, Command::Back].map(|command| device.press(command));
    hints(hud, device, &[(&[select], "SELECT"), (&[back], "BACK")]);
}

fn draw_row(hud: &mut Hud, page: &NetworkPage, row: usize, title: &str, detail: &str) {
    let y = FIRST_ROW - ROW * row as f32;
    let area = [LEFT, y, WIDTH, ROW - 1.0];
    let share = hud.fade(("network", row), page.selected == row, BUTTON_FADE_SECONDS);
    hud.rect(area, mix(faded(BUTTON, 0.6), BUTTON_SELECTED, share));
    hud.rect([LEFT, y, 0.8, ROW - 1.0], faded(GREEN, share));
    let style = Style::new(Face::Title, 3.4, WHITE).italic();
    hud.text_within(title, [LEFT + 6.0, y], WIDTH / 2.0 - 8.0, style);
    let detail_style = Style::new(Face::Regular, 3.0, faded(WHITE, 0.8));
    hud.text_within(detail, [LEFT + WIDTH / 2.0, y], WIDTH / 2.0 - 4.0, detail_style);
    hud.hot(area, row);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> NetworkPage {
        let server =
            Found { address: "10.0.0.2:2350".into(), name: "Den".into(), players: None, track: None };
        NetworkPage { found: vec![server], ..NetworkPage::default() }
    }

    #[test]
    fn a_server_is_joined_by_choosing_it_or_by_its_address() {
        let (mut page, packs) = (page(), Path::new(""));
        assert_eq!(page.command(Command::Select, packs), Outcome::Host(Guests::Gearbox));
        page.command(Command::Down, packs);
        assert_eq!(page.command(Command::Select, packs), Outcome::Host(Guests::Trackmania));
        page.command(Command::Down, packs);
        assert_eq!(page.command(Command::Select, packs), Outcome::Stay);
        assert!(page.error.is_some());
        assert!(page.catch_key(KeyCode::Digit1, "10.0 0.7\n"));
        page.catch_key(KeyCode::Backspace, "");
        assert_eq!(page.command(Command::Select, packs), Outcome::Join("10.00.".into()));
        page.point(4);
        assert!(!page.catch_key(KeyCode::Digit1, "1"));
        assert_eq!(page.command(Command::Select, packs), Outcome::Join("10.0.0.2:2350".into()));
        page.command(Command::Down, packs);
        assert_eq!(page.command(Command::Select, packs), Outcome::Leave);
    }

    #[test]
    fn only_leaving_works_while_waiting() {
        let mut page = NetworkPage { waiting: Some("Joining"), ..page() };
        assert_eq!(page.command(Command::Select, Path::new("")), Outcome::Stay);
        assert_eq!(page.command(Command::Back, Path::new("")), Outcome::Leave);
    }
}
