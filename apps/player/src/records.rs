//! Sends the player's best runs to their private server, which drives them again. Nadeo gets none.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use gearbox_platform::{fs, own_server, thread};

use crate::best;

const FOUND: u16 = 200;
/// The server can't drive this run, or doesn't have the track.
const REFUSED: [u16; 2] = [404, 422];

/// The server drives one run at a time.
static SENDING: Mutex<()> = Mutex::new(());

/// Send the best run on a track that was just driven.
pub fn send(uid: &str) {
    if !is_wanted() {
        return;
    }
    let uid = uid.to_owned();
    thread::spawn(move || {
        if let Err(error) = send_now(&uid) {
            gearbox_platform::log!("the record on {uid}: {error:#}");
        }
    });
}

/// Send the runs that the server doesn't have yet, like those from before there was one.
pub fn send_missing() {
    if !is_wanted() {
        return;
    }
    thread::spawn(|| {
        if let Err(error) = find_missing() {
            gearbox_platform::log!("sending records: {error:#}");
        }
    });
}

/// Tests only send what they drive to a server that they name.
fn is_wanted() -> bool {
    own_server::is_set() && (!cfg!(test) || std::env::var_os("GEARBOX_SERVER").is_some())
}

fn find_missing() -> Result<()> {
    let (status, content) = own_server::ask("/gearbox/records", None).map_err(anyhow::Error::msg)?;
    anyhow::ensure!(status == FOUND, "the server answered with status {status}");
    let known: HashMap<String, Option<u32>> = serde_json::from_slice(&content)?;
    for (uid, time) in best::known_times() {
        let is_missing = known.get(&uid).is_some_and(|known| known.is_none_or(|known| time < known));
        if is_missing && best::run_file(&uid).is_some_and(fs::is_file) {
            send_now(&uid)?;
        }
    }
    Ok(())
}

fn send_now(uid: &str) -> Result<()> {
    let _turn = SENDING.lock().unwrap_or_else(PoisonError::into_inner);
    let run = fs::read_to_string(best::run_file(uid).context("the track has no usable id")?)?;
    let path = format!("/gearbox/records/{uid}");
    match own_server::ask(&path, Some(&run)).map_err(anyhow::Error::msg)? {
        (FOUND, _) => Ok(()),
        // The others may still be good.
        (status, reason) if REFUSED.contains(&status) => {
            gearbox_platform::log!("the record on {uid}: {}", String::from_utf8_lossy(&reason));
            Ok(())
        }
        (status, reason) => bail!("{} (status {status})", String::from_utf8_lossy(&reason)),
    }
}
