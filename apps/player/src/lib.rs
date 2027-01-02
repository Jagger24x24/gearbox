//! The player: a window, a page or an app that draws the game and hands it what the user does.

#[cfg(target_os = "android")]
mod android;
mod best;
mod campaign_page;
mod chat;
mod clips;
mod clones;
mod controller;
mod controls;
mod date;
mod events;
mod formatted;
mod game;
mod game_files;
mod game_menu;
mod garage_page;
mod home;
mod hotseat;
mod hotseat_hud;
mod hotseat_page;
mod hud;
mod icons;
mod maps;
mod match_settings;
mod memory;
mod menu;
mod menu_car;
mod menu_painter;
mod mixer;
mod mode_window;
mod music;
mod nadeo;
mod network_page;
#[cfg_attr(target_arch = "wasm32", path = "web/online.rs")]
mod online;
mod page_input;
mod play_page;
mod plugins;
mod podium;
mod profile;
mod question;
mod race;
mod race_hud;
mod race_menu;
mod records;
mod replay_file;
mod rivals;
mod rounds;
mod save_window;
mod screens;
mod scripted_race;
mod settings;
mod settings_page;
mod settings_script;
mod setup;
mod showroom;
#[cfg_attr(target_arch = "wasm32", path = "web/sign_pictures.rs")]
mod sign_pictures;
mod sound;
#[cfg_attr(target_arch = "wasm32", path = "web/speakers.rs")]
mod speakers;
mod splitscreen;
mod teams;
mod texts;
mod theme;
mod title_bar;
mod touch;
mod track_browser;
mod version;
mod video;
mod wardrobe;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(not(target_arch = "wasm32"))]
mod window;
mod world;

#[cfg(test)]
mod drive_test;

#[cfg(not(target_arch = "wasm32"))]
use anyhow::{Result, ensure};
#[cfg(not(target_arch = "wasm32"))]
use gearbox_packs::install::Game;

#[cfg(not(target_arch = "wasm32"))]
const USAGE: &str = "usage: gearbox-player [--game DIR] [MAP]

Drive a .Map.Gbx with the models of your Trackmania installation.
Without MAP, start at the home screen, where PLAY > LOCAL > PLAY A TRACK
lists your maps and downloads. Type there to search.

The usual controls, which SETTINGS can change:

                     keyboard            PS5 controller
  accelerate         Up, W               R2, Cross
  brake              Down, S             L2, Square
  steer              Left/Right, A/D     left stick, D-pad
  respawn            Enter, Backspace    Triangle
  restart            Delete, R           Circle
  camera             1, 2, 3 or C        R1
  pause              Esc                 Options
  full screen        F11

The same camera key again switches to its other view.
Respawn again during the delay for a standing start.
Other controllers use the buttons in the same places.";

/// The page calls [`web`] instead.
#[cfg(target_arch = "wasm32")]
pub fn main() {}

#[cfg(not(target_arch = "wasm32"))]
pub fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|argument| argument == "--help" || argument == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let (game, map) = window::parse(arguments.into_iter())?;
    if let Some(map) = &map {
        ensure!(map.is_file(), "no map at {}", map.display());
    }
    window::run(winit::event_loop::EventLoop::with_user_event(), Game::locate(game.as_deref())?, map)
}
