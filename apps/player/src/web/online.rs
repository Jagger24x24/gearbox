//! Pages may not open the connections that the game's servers want, so browsers play alone.

use std::path::Path;

use anyhow::{Result, bail};
use gearbox_engine::Controls;
use gearbox_render::frame::Frame;

use crate::race::Race;

pub use crate::rivals::{Found, Guests, News, Rank, Rival, Room};

pub const IS_POSSIBLE: bool = false;

pub struct Search;

impl Search {
    pub fn start(_: &Path) -> Self {
        Self
    }

    pub fn take(&self) -> Option<Result<Vec<Found>>> {
        Some(Ok(Vec::new()))
    }
}

pub fn check_host(_: Guests) -> Result<()> {
    Ok(())
}

pub fn ask_room(_: &str) -> Result<Room> {
    bail!("a browser can't join a room")
}

/// There is never one.
pub struct Online(std::convert::Infallible);

impl Online {
    pub fn join(_: &str, _: &str, _: String, _: &Path) -> Result<Self> {
        bail!("a browser can't join a server")
    }

    pub fn join_room(_: Room, _: &str, _: &Path) -> Result<Self> {
        bail!("a browser can't join a room")
    }

    pub fn host(_: &Path, _: &str, _: String, _: &Path, _: Guests) -> Result<Self> {
        bail!("a browser can't open a server")
    }

    pub fn is_host(&self) -> bool {
        match self.0 {}
    }

    pub fn play(&self, _: &Path) -> Result<()> {
        match self.0 {}
    }

    pub fn loaded(&self) {
        match self.0 {}
    }

    pub fn listen(&mut self, _: Option<&mut Race>) -> Vec<News> {
        match self.0 {}
    }

    pub fn starts(&mut self) -> bool {
        match self.0 {}
    }

    pub fn is_corrected(&self) -> bool {
        match self.0 {}
    }

    pub fn say(&self, _: String) {
        match self.0 {}
    }

    pub fn watch(&mut self, _: bool) {
        match self.0 {}
    }

    pub fn restart(&mut self) {
        match self.0 {}
    }

    pub fn drive(&mut self, _: &mut Race, _: &[(f32, Controls)]) {
        match self.0 {}
    }

    pub fn ranking(&self) -> Vec<Rank> {
        match self.0 {}
    }

    pub fn others(&self, _: &Race) -> Vec<gearbox_menus::Rival> {
        match self.0 {}
    }

    pub fn rivals(&mut self, _: &Frame) -> Vec<Rival> {
        match self.0 {}
    }
}
