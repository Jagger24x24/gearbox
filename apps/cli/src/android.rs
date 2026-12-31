//! Copying what the player needs of the game to a phone.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use gearbox_packs::install::{self, Game};
use gearbox_packs::store::Store;

use crate::web::{assets_dir, shared_files};

const USAGE: &str = "usage: gearbox android <command>

  copy [DIR]                    copy the game's files and yours to the phone on the USB cable

DIR is where `gearbox web pack` put the assets: ~/.local/share/gearbox-web/assets unless given.
apps/player/android/build.sh makes the app, which has to be installed first.

The assets belong to Nadeo. They are for playing on your own devices, not for others.";

/// The app's own folder, which it may read without asking.
const APP: &str = "/sdcard/Android/data/dev.gearbox.player/files";

/// Next to the packs, for the key of the messages in rooms.
const PROGRAM: &str = "Trackmania.exe";

/// The plugins that the player has here.
const PLUGINS: &str = "openplanet/Plugins";

pub fn main(args: Vec<String>, game: Option<&Path>) -> Result<()> {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["copy"] => copy(&Game::locate(game)?, assets_dir()),
        ["copy", dir] if !dir.starts_with('-') => copy(&Game::locate(game)?, dir.into()),
        ["-h" | "--help"] | [] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

fn copy(game: &Game, assets: PathBuf) -> Result<()> {
    ensure!(Store::is_in(&assets), "no assets in {0}: run `gearbox web pack {0}`", assets.display());
    let plugins = (install::data_dir().join(PLUGINS), format!("/kept/data/gearbox/{PLUGINS}"));
    let program = (game.packs.with_file_name(PROGRAM), format!("/drive_c/Trackmania/{PROGRAM}"));
    for (from, to) in shared_files(game, assets).into_iter().chain([program, plugins]) {
        if !from.exists() {
            continue;
        }
        println!("{}", from.display());
        let to = format!("{APP}{to}");
        // What is in a folder goes into the other one, not the folder itself.
        let (from, folder) = if from.is_dir() {
            (from.join("."), to.as_str())
        } else {
            (from, to.rsplit_once('/').map_or(APP, |(folder, _)| folder))
        };
        adb(Command::new("adb").args(["shell", "mkdir", "-p", &quoted(folder)]))?;
        // Files that are there already stay as they are.
        adb(Command::new("adb").args(["push", "--sync"]).arg(from).arg(&to))?;
    }
    // What adb makes belongs to the phone's shell, and the app couldn't even look into the folders.
    adb(Command::new("adb")
        .args(["shell", "find", APP, "-user", "shell", "-exec", "chmod", "a+rwX", "{}", "+"]))
}

/// A text as one word for the phone's shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn adb(command: &mut Command) -> Result<()> {
    let status = command.status().context("starting adb, which is part of Android's platform-tools")?;
    ensure!(status.success(), "adb failed. Is the phone connected, and does it allow USB debugging?");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_one_word() {
        assert_eq!(quoted("/a b/$(c)"), "'/a b/$(c)'");
        assert_eq!(quoted("it's"), r"'it'\''s'");
    }
}
