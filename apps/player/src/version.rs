//! The version of the installed game, written as its home screen does.

use anyhow::{Context, Result};
use gearbox_packs::install::Game as Install;
use gearbox_packs::packs::PackSet;
use gearbox_platform::fs;
use serde::Deserialize;

/// The game's date and time formats, with a 0 for every digit.
const BUILD: &str = "000000000000";
const PROGRAM: &str = "0000-00-00_00_00";
const YEAR_DIGITS: usize = 4;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Build {
    title_update: String,
    version: String,
}

pub fn load(install: &Install, packs: &PackSet) -> Result<String> {
    let build: Build = serde_json::from_slice(&packs.read_path("Media\\BuildInfo.json")?)?;
    let program = install.packs.with_file_name("Trackmania.exe");
    let program = fs::read(&program).with_context(|| program.display().to_string())?;
    let written = newest_date(&program).context("the game's program has no date")?;
    Ok(short(&build, &written))
}

fn short(build: &Build, program: &str) -> String {
    let title =
        if follows(build.version.as_bytes(), BUILD) { &build.version[YEAR_DIGITS..] } else { &build.version };
    let digits: String = program.chars().filter(char::is_ascii_digit).skip(YEAR_DIGITS).collect();
    format!("{}-T{title}-E{digits}", build.title_update)
}

/// The program holds its own date, and older ones of formats it can still read.
fn newest_date(program: &[u8]) -> Option<String> {
    let dates = program.windows(PROGRAM.len()).filter(|bytes| bytes[0] == b'2' && follows(bytes, PROGRAM));
    dates.max().map(|date| String::from_utf8_lossy(date).into_owned())
}

fn follows(bytes: &[u8], format: &str) -> bool {
    let fits =
        |(byte, wanted): (&u8, u8)| if wanted == b'0' { byte.is_ascii_digit() } else { *byte == wanted };
    bytes.len() == format.len() && bytes.iter().zip(format.bytes()).all(fits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_written_like_in_the_game() {
        let program = b"..2020-07-09_00_00\0..2026-02-02_17_51\0 2026-13";
        let written = newest_date(program).unwrap();
        let build = Build { title_update: "17.1".into(), version: "202602021212".into() };
        assert_eq!(short(&build, &written), "17.1-T02021212-E02021751");
        assert_eq!(newest_date(b"no date here"), None);
    }
}
