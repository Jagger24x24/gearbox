//! What everybody on a server is shown by.

use std::path::PathBuf;

use gearbox_render::frame::Frame;

/// Who can join a server of this player's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Guests {
    #[default]
    Gearbox,
    /// The game too, with its own dedicated server.
    Trackmania,
}

/// A server on this network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub address: String,
    pub name: String,
    /// How many play there and what. The game's own servers don't tell.
    pub players: Option<u8>,
    pub track: Option<String>,
}

/// What changes everything.
pub enum News {
    /// The next track, as a file.
    Map(PathBuf),
    /// A player says something to everybody.
    Chat { name: String, text: String },
    /// We are no longer on the server, for this reason.
    Closed(String),
}

/// A row of the ranking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rank {
    pub name: String,
    pub best_ms: Option<u32>,
    pub is_me: bool,
}

/// Somebody else's car.
pub struct Rival {
    /// What the server calls them.
    pub number: u8,
    pub name: String,
    /// 0 without a time.
    pub rank: usize,
    pub frame: Frame,
}

/// The way into a room, which is good once.
pub struct Room {
    pub address: String,
    pub ticket: String,
}
