//! The player in a browser: making its assets small and serving them.

mod pack;
mod reduce;
mod relay;
mod serve;

use std::path::{Path, PathBuf};

pub use serve::shared_files;

use anyhow::{Context, Result, bail};
use gearbox_packs::install::Game;

const PORT: u16 = 8321;

const USAGE: &str = "usage: gearbox web <command>

  pack [DIR]                    write the assets the player needs, small enough to stream
  serve [DIR] [--page DIR] [--port N]
                                let a browser on this computer play with them

DIR is where the assets are: ~/.local/share/gearbox-web/assets unless given.
apps/player/web/build.sh makes the page, in target/web.

The assets belong to Nadeo. They are for playing on your own devices, not for others.";

pub fn main(args: Vec<String>, game: Option<&Path>) -> Result<()> {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["pack"] => pack::pack(&Game::locate(game)?, &assets_dir()),
        ["pack", dir] if !dir.starts_with('-') => pack::pack(&Game::locate(game)?, &PathBuf::from(dir)),
        ["serve", ref options @ ..] => start_server(&Game::locate(game)?, options),
        ["-h" | "--help"] | [] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

pub fn assets_dir() -> PathBuf {
    gearbox_packs::install::data_dir().with_file_name("gearbox-web").join("assets")
}

fn start_server(game: &Game, options: &[&str]) -> Result<()> {
    let (mut assets, mut page, mut port) = (assets_dir(), PathBuf::from("target/web"), PORT);
    let mut options = options.iter();
    while let Some(&option) = options.next() {
        match option {
            "--page" => page = options.next().context("--page needs a folder")?.into(),
            "--port" => port = options.next().context("--port needs a number")?.parse()?,
            _ if option.starts_with('-') => bail!("{USAGE}"),
            _ => assets = option.into(),
        }
    }
    serve::serve(game, page, assets, port)
}
