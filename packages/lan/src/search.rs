//! Find the servers on this network.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::ops::RangeInclusive;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::client::{PORT, ask_name, is_local};
use crate::link::next_datagram;
use crate::message::{GAME, VERSION, short};
use crate::packet::{self, Form};

/// Where servers are looked for. One that finds a port taken uses the next.
pub const PORTS: RangeInclusive<u16> = PORT..=PORT + 3;
const ANSWERS_WITHIN: Duration = Duration::from_millis(400);
/// How many letters of a name to believe.
const LONGEST_NAME: usize = 100;
/// What our servers are asked with. The game says more, and couldn't use their answer.
pub const QUESTION: &[u8] = &[];
/// A number that comes back with the answers of the game's servers.
const NUMBER: u32 = 0x6765_6172;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub address: SocketAddr,
    pub name: String,
    /// Only our own servers tell how many play there, and what.
    pub game: Option<(u8, String)>,
}

/// What a server answers to a search: a number of its own, for it can hear a search twice, the number
/// of its players, its name and its track's.
pub fn answer(number: u32, players: u8, name: &str, track: &str) -> Vec<u8> {
    let texts = [name, track].map(|text| [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat());
    packet::plain(Form::Found, &[&number.to_le_bytes()[..], &[players], &texts.concat()].concat())
}

fn read_answer(from: SocketAddr, datagram: &[u8]) -> Option<(u32, Found)> {
    let (Form::Found, body) = packet::read_plain(datagram)? else { return None };
    let (number, rest) = body.split_first_chunk::<4>()?;
    let (&players, rest) = rest.split_first()?;
    let (name, rest) = take_text(rest)?;
    let (track, _) = take_text(rest)?;
    Some((u32::from_le_bytes(*number), Found { address: from, name, game: Some((players, track)) }))
}

fn take_text(body: &[u8]) -> Option<(String, &[u8])> {
    let (size, rest) = body.split_first_chunk::<4>()?;
    let (text, rest) = rest.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    Some((std::str::from_utf8(text).ok()?.chars().take(LONGEST_NAME).collect(), rest))
}

/// What the game asks: for a server of this game and version, with a number that comes back.
fn game_question() -> Vec<u8> {
    let number = NUMBER.to_le_bytes();
    packet::plain(
        Form::Search,
        &[&short(GAME)[..], &short(VERSION), &number, &short(""), &short("")].concat(),
    )
}

/// Whether this is how one of the game's servers answers. The rest names its computer and addresses.
fn is_game_answer(datagram: &[u8]) -> bool {
    let Some((Form::Found, body)) = packet::read_plain(datagram) else { return false };
    let game = short(GAME);
    body.starts_with(&NUMBER.to_le_bytes()) && body.windows(game.len()).any(|part| part == game)
}

/// Look for a moment.
pub fn search(packs: &Path) -> Result<Vec<Found>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    let questions = [packet::plain(Form::Search, QUESTION), game_question()];
    for port in PORTS {
        for address in [Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST] {
            for question in &questions {
                // Without a network there is still this computer.
                let _ = socket.send_to(question, (address, port));
            }
        }
    }
    let mut found: Vec<(u32, Found)> = Vec::new();
    let mut of_game: Vec<(Vec<u8>, SocketAddr)> = Vec::new();
    let start = Instant::now();
    while start.elapsed() < ANSWERS_WITHIN {
        let Some((datagram, from)) = next_datagram(&socket) else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        if !is_local(from.ip()) {
            continue;
        }
        // A server hears a search on each of its addresses, and answers the same each time.
        if is_game_answer(&datagram) {
            if of_game.iter().all(|(known, _)| *known != datagram) {
                of_game.push((datagram, from));
            }
        } else if let Some((number, server)) = read_answer(from, &datagram)
            && found.iter().all(|(known, _)| *known != number)
        {
            found.push((number, server));
        }
    }
    let names = of_game.into_iter().filter_map(|(_, address)| {
        // One that doesn't tell its name wouldn't let us in either.
        Some(Found { address, name: ask_name(address, packs).ok()?, game: None })
    });
    Ok(found.into_iter().map(|(_, server)| server).chain(names).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_tells_who_plays_what() {
        let from = SocketAddr::from(([192, 168, 1, 5], 2351));
        let found = Found { address: from, name: "At home".into(), game: Some((3, "Fall 2026 - 01".into())) };
        let answer = answer(77, 3, "At home", "Fall 2026 - 01");
        assert_eq!(read_answer(from, &answer), Some((77, found)));
        assert_eq!(read_answer(from, &answer[..20]), None);
        assert_eq!(read_answer(from, &packet::plain(Form::Search, QUESTION)), None);
        assert!(!is_game_answer(&answer));
    }

    #[test]
    fn the_game_servers_are_recognized() {
        let number = NUMBER.to_le_bytes();
        let names = [short("Trackmania"), short(GAME), short(VERSION), short("a-computer")].concat();
        assert!(is_game_answer(&packet::plain(Form::Found, &[&number[..], &names].concat())));
        assert!(!is_game_answer(&packet::plain(Form::Found, &[&[0; 4][..], &names].concat())));
        assert!(!is_game_answer(&game_question()));
    }
}
