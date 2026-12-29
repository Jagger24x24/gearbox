//! What the menus offer, and which entry is selected.

use crate::controls::Action;
use crate::save_window::SaveWindow;
use crate::settings_page::SettingsPage;
use crate::setup::Setup;

/// A list of entries with one selected.
pub struct Menu<T: 'static> {
    pub items: &'static [T],
    pub selected: usize,
}

impl<T: Copy + 'static> Menu<T> {
    pub fn new(items: &'static [T]) -> Self {
        Self { items, selected: 0 }
    }

    /// Move the selection, and continue at the other end.
    pub fn step(&mut self, by: isize) {
        self.selected = (self.selected as isize + by).rem_euclid(self.items.len() as isize) as usize;
    }

    pub fn chosen(&self) -> T {
        self.items[self.selected]
    }

    pub fn point(&mut self, item: usize) {
        if item < self.items.len() {
            self.selected = item;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeItem {
    Play,
    Clubs,
    Create,
    Learn,
    News,
    UbisoftConnect,
    Settings,
}

impl HomeItem {
    /// In the order of the game's own home screen.
    pub const ALL: [Self; 7] = [
        Self::Play,
        Self::Clubs,
        Self::Create,
        Self::Learn,
        Self::News,
        Self::UbisoftConnect,
        Self::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Play => "PLAY",
            Self::Clubs => "CLUBS",
            Self::Create => "CREATE",
            Self::Learn => "LEARN",
            Self::News => "NEWS",
            Self::UbisoftConnect => "UBISOFT CONNECT",
            Self::Settings => "SETTINGS",
        }
    }

    /// Why an entry that only works in the game can't open.
    pub fn notice(self) -> Option<[&'static str; 2]> {
        Some(match self {
            Self::Play | Self::Create | Self::Settings => return None,
            Self::Learn => ["The tutorials are part of Trackmania.", "Every map you have is under PLAY."],
            Self::Clubs | Self::News => {
                ["This comes from Nadeo's servers.", "The game's menus didn't start."]
            }
            Self::UbisoftConnect => ["Ubisoft Connect needs the game.", "This player works offline."],
        })
    }
}

/// A window over the current screen, which takes all the input.
pub enum Popup {
    Settings(Box<SettingsPage>),
    /// Tells why something doesn't work here.
    Notice([&'static str; 2]),
    /// Sorts the tracks. Holds the selected row.
    Sort(usize),
    /// Asks for the name of a replay.
    SaveReplay(SaveWindow),
    /// Asks who plays, at the first start.
    Setup(Setup),
    /// Waits for a key or a button for an action, or for nothing any more.
    Press {
        action: Option<Action>,
        on_keyboard: bool,
    },
    /// Asks whether to quit.
    Quit(Menu<bool>),
}

impl Popup {
    pub fn quit() -> Self {
        Self::Quit(Menu::new(&[false, true]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_wraps_around_and_pointing_stays_inside() {
        let mut menu = Menu::new(&HomeItem::ALL);
        menu.step(-1);
        assert_eq!(menu.chosen(), HomeItem::Settings);
        menu.step(2);
        assert_eq!(menu.chosen(), HomeItem::Clubs);
        menu.point(99);
        assert_eq!(menu.chosen(), HomeItem::Clubs);
    }
}
